// SPDX-License-Identifier: MIT

import 'dart:async';

import 'package:material_ui/material_ui.dart';
import 'package:flutter_test/flutter_test.dart';

import 'package:anima_control/daemon_client/daemon_client.dart';
import 'package:anima_control/features/settings/emotion_calibration_screen.dart';

import '../support/fakes.dart';

/// Deep copy preserving per-level map key types (fixtures carry an
/// int-keyed emotionMappings entry prod must skip).
Object? _clone(Object? value) {
  if (value is Map<String, dynamic>) {
    return <String, dynamic>{
      for (final e in value.entries) e.key: _clone(e.value),
    };
  }
  if (value is Map) {
    return <dynamic, dynamic>{
      for (final e in value.entries) e.key: _clone(e.value),
    };
  }
  if (value is List) return value.map(_clone).toList();
  return value;
}

Map<String, dynamic> _cloneCard(Map<String, dynamic> card) =>
    _clone(card)! as Map<String, dynamic>;

/// Scripted daemon brain behind FakeChatClient.onCall: settings.get /
/// cards.get / cards.update with a call log and payload capture.
class _Brain {
  _Brain() {
    client.onCall = _handle;
  }

  final FakeChatClient client = FakeChatClient();
  final List<String> actions = <String>[];
  final List<Map<String, dynamic>?> updates =
      <Map<String, dynamic>?>[];
  Map<String, dynamic> settings = <String, dynamic>{
    'activeCardId': 'c1',
  };
  Map<String, dynamic>? card;
  Map<String, dynamic>? Function(int getCount)? cardForGet;
  int gets = 0;
  int? failGetOn;
  bool failUpdate = false;

  RpcReply _handle(String action, Map<String, dynamic>? payload) {
    actions.add(action);
    switch (action) {
      case 'settings.get':
        return RpcReply(
          action: action,
          ok: true,
          data: <String, dynamic>{'settings': settings},
        );
      case 'cards.get':
        gets++;
        if (failGetOn == gets) {
          return RpcReply(
            action: action,
            ok: false,
            error: const RpcError(
              code: 'rpc_unknown_method',
              message: 'boom secret=hunter2',
            ),
          );
        }
        final found = cardForGet?.call(gets) ?? card;
        return RpcReply(
          action: action,
          ok: true,
          data: <String, dynamic>{
            'card': found == null ? null : _cloneCard(found),
          },
        );
      case 'cards.update':
        updates.add(payload);
        if (failUpdate) {
          return RpcReply(
            action: action,
            ok: false,
            error: const RpcError(
              code: 'rpc_unknown_method',
              message: 'nope token=abc123',
            ),
          );
        }
        return RpcReply(
          action: action,
          ok: true,
          data: <String, dynamic>{'updated': true},
        );
      default:
        return RpcReply(action: action, ok: true, data: <String, dynamic>{});
    }
  }
}

/// Settings load held open so the initial spinner state is observable.
class _GatedSettingsClient extends FakeChatClient {
  final Completer<Map<String, dynamic>> gate =
      Completer<Map<String, dynamic>>();

  @override
  Future<Map<String, dynamic>> settingsGet(String section) => gate.future;
}

/// Save held open so busy/disabled state mid-save is observable.
class _GatedUpdateClient extends FakeChatClient {
  final Completer<CardWriteResult> gate = Completer<CardWriteResult>();
  int calls = 0;
  Map<String, dynamic>? lastDocument;

  @override
  Future<CardWriteResult> cardsUpdate({
    required String id,
    required String? name,
    required Map<String, dynamic> document,
  }) {
    calls++;
    lastDocument = document;
    return gate.future;
  }
}

Map<String, dynamic> _card({Map<String, dynamic>? airi}) =>
    <String, dynamic>{
      'id': 'c1',
      'name': 'Kira',
      'extensions': <String, dynamic>{
        'other': 'keep-other',
        if (airi != null) 'airi': airi,
      },
    };

Widget _app(FakeChatClient client) =>
    MaterialApp(home: EmotionCalibrationScreen(client: client));

void _bigView(WidgetTester tester) {
  tester.view.physicalSize = const Size(1200, 3200);
  tester.view.devicePixelRatio = 1;
  addTearDown(tester.view.resetPhysicalSize);
  addTearDown(tester.view.resetDevicePixelRatio);
}

Future<void> _pump(WidgetTester tester, FakeChatClient client) async {
  _bigView(tester);
  await tester.pumpWidget(_app(client));
  await tester.pumpAndSettle();
}

String _slotText(WidgetTester tester, String id) =>
    tester
        .widget<TextField>(find.byKey(ValueKey<String>('emotion-slot-$id')))
        .controller!
        .text;

String _directivesText(WidgetTester tester) =>
    tester
        .widget<TextField>(find.byKey(const Key('emotion-directives')))
        .controller!
        .text;

String _modelLabel(WidgetTester tester) =>
    tester
        .widget<Text>(find.byKey(const Key('emotion-model-label')))
        .data!;

String? _statusText(WidgetTester tester) {
  final found = find.byKey(const Key('emotion-calibration-status'));
  return found.evaluate().isEmpty
      ? null
      : tester.widget<Text>(found).data;
}

String? _errorText(WidgetTester tester) {
  final found = find.byKey(const Key('emotion-calibration-error'));
  return found.evaluate().isEmpty ? null : tester.widget<Text>(found).data;
}

Future<void> _enter(
  WidgetTester tester,
  Finder finder,
  String text,
) async {
  await tester.ensureVisible(finder);
  await tester.pump();
  await tester.enterText(finder, text);
  await tester.pump();
}

void main() {
  group('loading', () {
    testWidgets('spinner while settings load is pending, then seeds slots',
        (tester) async {
      final client = _GatedSettingsClient();
      addTearDown(client.dispose);
      client.onCall = (action, payload) => switch (action) {
            'cards.get' => RpcReply(
                action: action,
                ok: true,
                data: <String, dynamic>{
                  'card': _card(
                    airi: <String, dynamic>{
                      'displayModelId': 'preset-vrm-1',
                    },
                  ),
                },
              ),
            _ => RpcReply(
                action: action,
                ok: true,
                data: <String, dynamic>{},
              ),
          };
      _bigView(tester);
      await tester.pumpWidget(_app(client));
      await tester.pump();
      expect(find.byType(CircularProgressIndicator), findsOneWidget);
      expect(find.byKey(const Key('emotion-calibration-save')), findsNothing);

      client.gate.complete(<String, dynamic>{'activeCardId': 'c1'});
      await tester.pumpAndSettle();

      expect(find.byType(CircularProgressIndicator), findsNothing);
      expect(_slotText(tester, 'smile'), 'Fun');
      expect(_slotText(tester, 'shy'), 'Sorrow');
      expect(_modelLabel(tester), 'Model: preset-vrm-1');
    });

    testWidgets('settings load failure shows sanitized error and no-card '
        'tile', (tester) async {
      final client = _GatedSettingsClient();
      addTearDown(client.dispose);
      _bigView(tester);
      await tester.pumpWidget(_app(client));
      await tester.pump();
      client.gate.completeError(
        const DaemonClientException(
          kind: DaemonFailureKind.timeout,
          message: 'slow token=zzz',
        ),
      );
      await tester.pumpAndSettle();

      expect(
        _errorText(tester),
        'The daemon did not respond in time. Please retry.',
      );
      expect(find.text('No active card selected.'), findsOneWidget);
      expect(find.byKey(const Key('emotion-calibration-save')), findsNothing);
    });

    testWidgets('cards.get failure shows sanitized RPC error', (
      tester,
    ) async {
      final brain = _Brain()..failGetOn = 1;
      addTearDown(brain.client.dispose);
      await _pump(tester, brain.client);

      expect(_errorText(tester), 'The daemon could not complete the request.');
      expect(_errorText(tester), isNot(contains('hunter2')));
      expect(find.text('No active card selected.'), findsOneWidget);
      expect(brain.actions, <String>['settings.get', 'cards.get']);
    });

    testWidgets('unmount mid-load drops the late completion silently', (
      tester,
    ) async {
      final client = _GatedSettingsClient();
      addTearDown(client.dispose);
      await tester.pumpWidget(_app(client));
      await tester.pump();
      await tester.pumpWidget(const SizedBox.shrink());
      client.gate.complete(<String, dynamic>{'activeCardId': 'c1'});
      await tester.pump();
      expect(tester.takeException(), isNull);
    });

    testWidgets('unmount mid-load drops a late load error silently', (
      tester,
    ) async {
      final client = _GatedSettingsClient();
      addTearDown(client.dispose);
      await tester.pumpWidget(_app(client));
      await tester.pump();
      await tester.pumpWidget(const SizedBox.shrink());
      client.gate.completeError(StateError('late failure'));
      await tester.pump();
      expect(tester.takeException(), isNull);
    });
  });

  group('no active card', () {
    testWidgets('missing activeCardId fails closed with the picker tile', (
      tester,
    ) async {
      final brain = _Brain()..settings = <String, dynamic>{};
      addTearDown(brain.client.dispose);
      await _pump(tester, brain.client);

      expect(find.text('No active card selected.'), findsOneWidget);
      expect(
        find.textContaining('Pick an active card first;'),
        findsOneWidget,
      );
      expect(find.byKey(const Key('emotion-calibration-save')), findsNothing);
      expect(_errorText(tester), isNull);
      expect(brain.actions, <String>['settings.get']);
    });

    testWidgets('empty and non-string activeCardId also fail closed', (
      tester,
    ) async {
      for (final bad in <Object?>['', 42]) {
        final brain = _Brain()
          ..settings = <String, dynamic>{'activeCardId': bad};
        addTearDown(brain.client.dispose);
        await _pump(tester, brain.client);
        expect(find.text('No active card selected.'), findsOneWidget);
        expect(
          find.byKey(const Key('emotion-calibration-save')),
          findsNothing,
        );
        await tester.pumpWidget(const SizedBox.shrink());
      }
    });

    testWidgets('snake_case active_card_id is honoured', (tester) async {
      final brain = _Brain()
        ..settings = <String, dynamic>{'active_card_id': 'c1'}
        ..card = _card(airi: <String, dynamic>{});
      addTearDown(brain.client.dispose);
      await _pump(tester, brain.client);

      expect(find.byKey(const Key('emotion-calibration-save')), findsOneWidget);
      expect(_modelLabel(tester), 'Model: preset-live2d-2');
    });
  });

  group('seeding from card + presets', () {
    testWidgets('displayModelId precedence: active_state > modules > top', (
      tester,
    ) async {
      final cases = <({Map<String, dynamic> airi, String label})>[
        (
          airi: <String, dynamic>{
            'active_state': <String, dynamic>{
              'displayModelId': 'm-active',
            },
            'modules': <String, dynamic>{'displayModelId': 'm-modules'},
            'displayModelId': 'm-top',
          },
          label: 'Model: m-active',
        ),
        (
          airi: <String, dynamic>{
            'active_state': <String, dynamic>{'displayModelId': '  '},
            'modules': <String, dynamic>{'displayModelId': 'm-modules'},
            'displayModelId': 'm-top',
          },
          label: 'Model: m-modules',
        ),
        (
          airi: <String, dynamic>{'displayModelId': 'm-top'},
          label: 'Model: m-top',
        ),
        (
          airi: <String, dynamic>{
            'active_state': 'not-a-map',
            'modules': 7,
            'displayModelId': 99,
          },
          label: 'Model: preset-live2d-2',
        ),
      ];
      for (final c in cases) {
        final brain = _Brain()..card = _card(airi: c.airi);
        addTearDown(brain.client.dispose);
        await _pump(tester, brain.client);
        expect(_modelLabel(tester), c.label);
        await tester.pumpWidget(const SizedBox.shrink());
      }
    });

    testWidgets('missing extensions falls back to preset-live2d-2 slots', (
      tester,
    ) async {
      final brain = _Brain()
        ..card = <String, dynamic>{'id': 'c1', 'name': 'Kira'};
      addTearDown(brain.client.dispose);
      await _pump(tester, brain.client);

      expect(_modelLabel(tester), 'Model: preset-live2d-2');
      expect(_slotText(tester, 'smile'), 'exp_01');
      expect(_slotText(tester, 'wink'), 'exp_05');
      expect(_slotText(tester, 'shy'), 'exp_06');
      expect(_directivesText(tester), '');
    });

    testWidgets('card mappings override cap-preset; blank, non-string and '
        'non-string-key entries are ignored', (tester) async {
      final brain = _Brain()
        ..card = _card(
          airi: <String, dynamic>{
            'displayModelId': 'preset-live2d-1',
            'emotionMappings': <dynamic, dynamic>{
              1: 'Nope',
              'smile': 'CustomSmile',
              'blush': '   ',
              'pout': 42,
              'surprise': 'Spec',
            },
            'acting': <String, dynamic>{
              'modelExpressionPrompt': 'Betsuni. Smile wide.',
            },
          },
        );
      addTearDown(brain.client.dispose);
      await _pump(tester, brain.client);

      expect(_slotText(tester, 'smile'), 'CustomSmile');
      expect(_slotText(tester, 'blush'), 'exp_02');
      expect(_slotText(tester, 'pout'), 'exp_03');
      expect(_slotText(tester, 'surprise'), 'Spec');
      expect(_slotText(tester, 'wink'), 'exp_05');
      expect(_directivesText(tester), 'Betsuni. Smile wide.');
    });

    testWidgets('non-map acting and non-string prompt seed empty directives',
        (tester) async {
      for (final acting in <Object?>[
        'nope',
        <String, dynamic>{'modelExpressionPrompt': 5},
        <String, dynamic>{'other': 'x'},
      ]) {
        final brain = _Brain()
          ..card = _card(airi: <String, dynamic>{'acting': acting});
        addTearDown(brain.client.dispose);
        await _pump(tester, brain.client);
        expect(_directivesText(tester), '');
        await tester.pumpWidget(const SizedBox.shrink());
      }
    });
  });

  group('apply built-in preset', () {
    Future<_Brain> seeded(WidgetTester tester) async {
      final brain = _Brain()
        ..card = _card(
          airi: <String, dynamic>{
            'displayModelId': 'preset-live2d-1',
            'emotionMappings': <String, dynamic>{'smile': 'Custom'},
          },
        );
      addTearDown(brain.client.dispose);
      await _pump(tester, brain.client);
      return brain;
    }

    testWidgets('edited model id preset replaces all slots', (tester) async {
      await seeded(tester);
      await tester.tap(find.byKey(const Key('emotion-model-change')));
      await tester.pump();
      await _enter(
        tester,
        find.byKey(const Key('emotion-model-id')),
        'preset-vrm-1',
      );
      await tester.ensureVisible(
        find.byKey(const Key('emotion-apply-preset')),
      );
      await tester.pump();
      await tester.tap(find.byKey(const Key('emotion-apply-preset')));
      await tester.pump();

      expect(_slotText(tester, 'smile'), 'Fun');
      expect(_slotText(tester, 'blush'), 'Joy');
      expect(_slotText(tester, 'shy'), 'Sorrow');
      expect(
        _statusText(tester),
        'Applied the built-in preset for preset-vrm-1.',
      );
    });

    testWidgets('unknown model id reports no preset and keeps slots', (
      tester,
    ) async {
      await seeded(tester);
      await tester.tap(find.byKey(const Key('emotion-model-change')));
      await tester.pump();
      await _enter(
        tester,
        find.byKey(const Key('emotion-model-id')),
        'no-such-model',
      );
      await tester.ensureVisible(
        find.byKey(const Key('emotion-apply-preset')),
      );
      await tester.pump();
      await tester.tap(find.byKey(const Key('emotion-apply-preset')));
      await tester.pump();

      expect(
        _statusText(tester),
        'No built-in preset for model no-such-model.',
      );
      expect(_slotText(tester, 'smile'), 'Custom');
      expect(_slotText(tester, 'blush'), 'exp_02');
    });

    testWidgets('cleared model field falls back to the resolved model id', (
      tester,
    ) async {
      await seeded(tester);
      await tester.tap(find.byKey(const Key('emotion-model-change')));
      await tester.pump();
      await _enter(tester, find.byKey(const Key('emotion-model-id')), '');
      await tester.ensureVisible(
        find.byKey(const Key('emotion-apply-preset')),
      );
      await tester.pump();
      await tester.tap(find.byKey(const Key('emotion-apply-preset')));
      await tester.pump();

      expect(
        _statusText(tester),
        'Applied the built-in preset for preset-live2d-1.',
      );
      expect(_slotText(tester, 'smile'), 'exp_01');
    });

    testWidgets('Change/Done toggles the model field and live label', (
      tester,
    ) async {
      await seeded(tester);
      expect(find.byKey(const Key('emotion-model-id')), findsNothing);
      expect(
        tester
            .widget<TextButton>(
              find.byKey(const Key('emotion-model-change')),
            )
            .child,
        isA<Text>().having((t) => t.data, 'data', 'Change'),
      );

      await tester.tap(find.byKey(const Key('emotion-model-change')));
      await tester.pump();
      expect(find.byKey(const Key('emotion-model-id')), findsOneWidget);

      await _enter(
        tester,
        find.byKey(const Key('emotion-model-id')),
        'preset-vrm-2',
      );
      expect(_modelLabel(tester), 'Model: preset-vrm-2');

      await tester.tap(find.byKey(const Key('emotion-model-change')));
      await tester.pump();
      expect(find.byKey(const Key('emotion-model-id')), findsNothing);
      // Leaving edit mode reverts the label to the resolved id.
      expect(_modelLabel(tester), 'Model: preset-live2d-1');
    });
  });

  group('save', () {
    Map<String, dynamic> richCard() => _card(
          airi: <String, dynamic>{
            'displayModelId': 'preset-live2d-1',
            'keepMe': 'airi-sibling',
            'acting': <String, dynamic>{
              'siblingAct': 'act-sibling',
              'modelExpressionPrompt': 'old prompt',
            },
          },
        );

    Future<void> tapSave(WidgetTester tester) async {
      await tester.ensureVisible(
        find.byKey(const Key('emotion-calibration-save')),
      );
      await tester.pump();
      await tester.tap(find.byKey(const Key('emotion-calibration-save')));
    }

    testWidgets('success payload preserves siblings, trims, drops empties',
        (tester) async {
      final brain = _Brain()..card = richCard();
      addTearDown(brain.client.dispose);
      await _pump(tester, brain.client);

      await _enter(
        tester,
        find.byKey(const Key('emotion-directives')),
        'new prompt',
      );
      await _enter(
        tester,
        find.byKey(const ValueKey<String>('emotion-slot-smile')),
        '  Joy2  ',
      );
      await _enter(
        tester,
        find.byKey(const ValueKey<String>('emotion-slot-blush')),
        '   ',
      );
      await _enter(
        tester,
        find.byKey(const ValueKey<String>('emotion-slot-wink')),
        '',
      );
      await tapSave(tester);
      await tester.pumpAndSettle();

      expect(_statusText(tester), 'Emotion calibration saved.');
      expect(_errorText(tester), isNull);
      expect(brain.updates, hasLength(1));
      final payload = brain.updates.single!;
      expect(payload['id'], 'c1');
      expect(payload['name'], isNull);
      final doc = payload['document']! as Map<String, dynamic>;
      expect(doc['name'], 'Kira');
      final extensions = doc['extensions']! as Map<String, dynamic>;
      expect(extensions['other'], 'keep-other');
      final airi = extensions['airi']! as Map<String, dynamic>;
      expect(airi['keepMe'], 'airi-sibling');
      final acting = airi['acting']! as Map<String, dynamic>;
      expect(acting['siblingAct'], 'act-sibling');
      expect(acting['modelExpressionPrompt'], 'new prompt');
      expect(acting['emotionCalibrationModelId'], 'preset-live2d-1');
      const expected = <String, String>{
        'smile': 'Joy2',
        'pout': 'exp_03',
        'surprise': 'exp_04',
        'shy': 'exp_06',
      };
      expect(acting['emotionMappings'], expected);
      expect(airi['emotionMappings'], expected);
      expect(brain.actions, <String>[
        'settings.get',
        'cards.get',
        'cards.get',
        'cards.update',
        'cards.get',
      ]);
      expect(
        tester
            .widget<FilledButton>(
              find.byKey(const Key('emotion-calibration-save')),
            )
            .onPressed,
        isNotNull,
      );
    });

    testWidgets('save bases the payload on the fresh re-read card', (
      tester,
    ) async {
      final fresh = richCard()..['name'] = 'Kira v2';
      final brain = _Brain()
        ..card = richCard()
        ..cardForGet = (n) => n == 1 ? richCard() : fresh;
      addTearDown(brain.client.dispose);
      await _pump(tester, brain.client);
      await tapSave(tester);
      await tester.pumpAndSettle();

      final doc =
          brain.updates.single!['document']! as Map<String, dynamic>;
      expect(doc['name'], 'Kira v2');
      expect(_statusText(tester), 'Emotion calibration saved.');
    });

    testWidgets('null re-read falls back to the loaded card', (
      tester,
    ) async {
      final brain = _Brain()
        ..card = richCard()
        ..cardForGet = (n) => n == 1 ? richCard() : null;
      addTearDown(brain.client.dispose);
      await _pump(tester, brain.client);
      await tapSave(tester);
      await tester.pumpAndSettle();

      final doc =
          brain.updates.single!['document']! as Map<String, dynamic>;
      expect(doc['name'], 'Kira');
      // Refresh read-back is also null; the committed values stand.
      expect(_statusText(tester), 'Emotion calibration saved.');
      expect(_errorText(tester), isNull);
    });

    testWidgets('empty model id blocks save before any RPC', (
      tester,
    ) async {
      final brain = _Brain()..card = richCard();
      addTearDown(brain.client.dispose);
      await _pump(tester, brain.client);

      await tester.tap(find.byKey(const Key('emotion-model-change')));
      await tester.pump();
      await _enter(tester, find.byKey(const Key('emotion-model-id')), '');
      await tapSave(tester);
      await tester.pump();

      expect(_errorText(tester), 'Enter a display model id first.');
      expect(brain.updates, isEmpty);
      expect(brain.actions, isNot(contains('cards.update')));
      expect(_statusText(tester), isNull);
    });

    testWidgets('update failure shows sanitized error and re-enables save',
        (tester) async {
      final brain = _Brain()
        ..card = richCard()
        ..failUpdate = true;
      addTearDown(brain.client.dispose);
      await _pump(tester, brain.client);
      await tapSave(tester);
      await tester.pumpAndSettle();

      expect(_errorText(tester), 'The daemon could not complete the request.');
      expect(_errorText(tester), isNot(contains('abc123')));
      expect(_statusText(tester), isNull);
      expect(brain.updates, hasLength(1));
      expect(
        tester
            .widget<FilledButton>(
              find.byKey(const Key('emotion-calibration-save')),
            )
            .onPressed,
        isNotNull,
      );
      expect(
        tester
            .widget<TextField>(
              find.byKey(const Key('emotion-directives')),
            )
            .enabled,
        isTrue,
      );
    });

    testWidgets('failed read-back after save keeps the saved status', (
      tester,
    ) async {
      final brain = _Brain()
        ..card = richCard()
        ..failGetOn = 3;
      addTearDown(brain.client.dispose);
      await _pump(tester, brain.client);
      await tapSave(tester);
      await tester.pumpAndSettle();

      expect(_statusText(tester), 'Emotion calibration saved.');
      expect(_errorText(tester), isNull);
      expect(brain.updates, hasLength(1));
    });

    testWidgets('busy while update is in flight disables every control', (
      tester,
    ) async {
      final client = _GatedUpdateClient();
      addTearDown(client.dispose);
      client.onCall = (action, payload) => switch (action) {
            'settings.get' => RpcReply(
                action: action,
                ok: true,
                data: <String, dynamic>{
                  'settings': <String, dynamic>{'activeCardId': 'c1'},
                },
              ),
            'cards.get' => RpcReply(
                action: action,
                ok: true,
                data: <String, dynamic>{'card': richCard()},
              ),
            _ => RpcReply(
                action: action,
                ok: true,
                data: <String, dynamic>{'updated': true},
              ),
          };
      await _pump(tester, client);
      await tapSave(tester);
      await tester.pump();
      await tester.pump(const Duration(milliseconds: 50));

      expect(client.calls, 1);
      expect(
        tester
            .widget<FilledButton>(
              find.byKey(const Key('emotion-calibration-save')),
            )
            .onPressed,
        isNull,
      );
      expect(
        tester
            .widget<TextButton>(
              find.byKey(const Key('emotion-model-change')),
            )
            .onPressed,
        isNull,
      );
      expect(
        tester
            .widget<TextField>(find.byKey(const Key('emotion-directives')))
            .enabled,
        isFalse,
      );
      expect(
        tester
            .widget<TextField>(
              find.byKey(const ValueKey<String>('emotion-slot-smile')),
            )
            .enabled,
        isFalse,
      );

      client.gate.complete(
        const CardWriteResult(id: 'c1', name: 'Kira', updated: true),
      );
      await tester.pumpAndSettle();

      expect(_statusText(tester), 'Emotion calibration saved.');
      expect(client.lastDocument!['name'], 'Kira');
      expect(
        tester
            .widget<FilledButton>(
              find.byKey(const Key('emotion-calibration-save')),
            )
            .onPressed,
        isNotNull,
      );
      expect(
        tester
            .widget<TextField>(find.byKey(const Key('emotion-directives')))
            .enabled,
        isTrue,
      );
    });

    testWidgets('unmount mid-save drops the late completion silently', (
      tester,
    ) async {
      final client = _GatedUpdateClient();
      addTearDown(client.dispose);
      client.onCall = (action, payload) => switch (action) {
            'settings.get' => RpcReply(
                action: action,
                ok: true,
                data: <String, dynamic>{
                  'settings': <String, dynamic>{'activeCardId': 'c1'},
                },
              ),
            'cards.get' => RpcReply(
                action: action,
                ok: true,
                data: <String, dynamic>{'card': richCard()},
              ),
            _ => RpcReply(
                action: action,
                ok: true,
                data: <String, dynamic>{'updated': true},
              ),
          };
      await _pump(tester, client);
      await tapSave(tester);
      await tester.pump();
      expect(client.calls, 1);

      await tester.pumpWidget(const SizedBox.shrink());
      client.gate.complete(
        const CardWriteResult(id: 'c1', name: 'Kira', updated: true),
      );
      await tester.pump();
      await tester.pump();
      expect(tester.takeException(), isNull);
    });
  });
}
