// SPDX-License-Identifier: GPL-3.0-or-later

// Round-trip coverage for the companion-avatar editor
// (lib/features/settings/avatar_model_settings_editor.dart). Each of the six
// daemon sections (stage-model, live2d, spine, mmd, positioning, stage-window)
// must load via settings.get, edit in memory, and write whole via settings.set
// with unknown keys preserved. A finite numeric is clamped into range; a
// present wrong-type value fails closed before settings.set.

import 'package:flutter/material.dart';
import 'package:flutter_test/flutter_test.dart';

import 'package:anima_control/daemon_client/daemon_client.dart';
import 'package:anima_control/features/settings/avatar_model_settings_editor.dart';

import 'support/fakes.dart';

void main() {
  // Per-section daemon blobs. Each carries an `extra` key the editor must
  // round-trip untouched.
  Map<String, dynamic> initialSections() => <String, dynamic>{
    'stage-model': <String, dynamic>{
      'modelId': 'vrm-1',
      'catalog': <Map<String, dynamic>>[],
      'extra': 'keep-stage',
    },
    'live2d': <String, dynamic>{
      'live2dFollowSpeed': 0.5,
      'live2dShadowEnabled': true,
      'extra': 'keep-live2d',
    },
    'spine': <String, dynamic>{
      'maxFps': 0,
      'renderScale': 1.0,
      'mixDuration': 0.2,
      'animationSpeed': 1.0,
      'idleAnimationEnabled': true,
      'scalePos': <String, dynamic>{'x': 0.0, 'y': 0.0, 'scale': 1.0},
      'extra': 'keep-spine',
    },
    'mmd': <String, dynamic>{
      'mmdIdleAnimationEnabled': true,
      'mmdRenderScale': 1.0,
      'extra': 'keep-mmd',
    },
    'positioning': <String, dynamic>{
      'models': <String, dynamic>{},
      'extra': 'keep-positioning',
    },
    'stage-window': <String, dynamic>{
      'x': 10.0,
      'y': null,
      'width': 450.0,
      'height': 600.0,
      'visible': true,
      'extra': 'keep-window',
    },
  };

  Future<FakeChatClient> pumpEditor(
    WidgetTester tester, {
    required Map<String, dynamic> sections,
    Map<String, Map<String, dynamic>>? writes,
  }) async {
    tester.view.physicalSize = const Size(1200, 2600);
    tester.view.devicePixelRatio = 1;
    addTearDown(tester.view.resetPhysicalSize);
    addTearDown(tester.view.resetDevicePixelRatio);

    final client = FakeChatClient()
      ..onCall = (action, payload) {
        if (action == 'settings.get') {
          final section = payload!['section'] as String;
          return RpcReply(
            action: action,
            ok: true,
            data: <String, dynamic>{
              'settings': sections[section] ?? <String, dynamic>{},
            },
          );
        }
        return RpcReply(action: action, ok: true, data: <String, dynamic>{});
      }
      ..onSet = (section, settings) {
        writes?[section] = settings;
      };
    addTearDown(client.dispose);

    await tester.pumpWidget(
      MaterialApp(home: AvatarModelSettingsEditor(client: client)),
    );
    await tester.pumpAndSettle();
    return client;
  }

  Finder fieldByLabel(String label) =>
      find.byKey(ValueKey<String>('field-$label'));

  Future<void> editField(
    WidgetTester tester,
    String label,
    String value,
  ) async {
    final finder = fieldByLabel(label);
    await tester.ensureVisible(finder);
    await tester.pumpAndSettle();
    await tester.enterText(finder, value);
    await tester.pumpAndSettle();
  }

  Future<void> tapSave(WidgetTester tester, String label) async {
    final button = tester.widget<FilledButton>(
      find.widgetWithText(FilledButton, label),
    );
    button.onPressed!();
    await tester.pumpAndSettle();
  }

  testWidgets('all six sections round-trip with unknown keys preserved', (
    tester,
  ) async {
    final writes = <String, Map<String, dynamic>>{};
    await pumpEditor(tester, sections: initialSections(), writes: writes);

    await editField(tester, 'Model id', 'vrm-2');
    await tapSave(tester, 'Save stage model');

    await editField(tester, 'Follow speed', '0.9');
    await tapSave(tester, 'Save Live2D');

    await editField(tester, 'Render scale', '2.0');
    await tapSave(tester, 'Save Spine');

    await editField(tester, 'MMD render scale', '1.5');
    await tapSave(tester, 'Save MMD');

    await tapSave(tester, 'Save positioning');

    await editField(tester, 'Window width (px)', '500');
    await editField(tester, 'Window X (px, blank = unset)', '100');
    await tapSave(tester, 'Save stage window');

    expect(
      writes.keys,
      containsAll(<String>[
        'stage-model',
        'live2d',
        'spine',
        'mmd',
        'positioning',
        'stage-window',
      ]),
    );

    expect(writes['stage-model']!['modelId'], 'vrm-2');
    expect(writes['stage-model']!['extra'], 'keep-stage');

    expect(writes['live2d']!['live2dFollowSpeed'], closeTo(0.9, 1e-9));
    expect(writes['live2d']!['extra'], 'keep-live2d');

    expect(writes['spine']!['renderScale'], closeTo(2.0, 1e-9));
    expect(writes['spine']!['extra'], 'keep-spine');

    expect(writes['mmd']!['mmdRenderScale'], closeTo(1.5, 1e-9));
    expect(writes['mmd']!['extra'], 'keep-mmd');

    expect(writes['positioning']!['extra'], 'keep-positioning');

    expect(writes['stage-window']!['width'], closeTo(500, 1e-9));
    expect(writes['stage-window']!['x'], closeTo(100, 1e-9));
    expect(writes['stage-window']!['y'], isNull);
    expect(writes['stage-window']!['visible'], isTrue);
    expect(writes['stage-window']!['extra'], 'keep-window');
  });

  testWidgets('an out-of-range numeric is clamped before it is written', (
    tester,
  ) async {
    final writes = <String, Map<String, dynamic>>{};
    await pumpEditor(tester, sections: initialSections(), writes: writes);

    await editField(tester, 'Follow speed', '5');
    await tapSave(tester, 'Save Live2D');

    expect(writes['live2d']!['live2dFollowSpeed'], 1.0);
  });

  testWidgets('editing two sections preserves unknown nested siblings', (
    tester,
  ) async {
    final sections = initialSections();
    (sections['spine'] as Map<String, dynamic>)['customSpine'] =
        <String, dynamic>{
          'nested': <String, dynamic>{'deep': 'keep-deep-spine'},
        };
    ((sections['spine'] as Map<String, dynamic>)['scalePos']
        as Map<String, dynamic>)['custom'] = 'keep-scale-custom';
    (sections['live2d'] as Map<String, dynamic>)['customLive2d'] =
        <String, dynamic>{
          'nested': <String, dynamic>{'deep': 'keep-deep-live2d'},
        };
    final writes = <String, Map<String, dynamic>>{};
    await pumpEditor(tester, sections: sections, writes: writes);

    await editField(tester, 'Follow speed', '0.75');
    await tapSave(tester, 'Save Live2D');

    await editField(tester, 'Render scale', '1.25');
    await tapSave(tester, 'Save Spine');

    expect(writes.keys, unorderedEquals(<String>['live2d', 'spine']));
    expect(writes['live2d']!['live2dFollowSpeed'], closeTo(0.75, 1e-9));
    expect(writes['live2d']!['extra'], 'keep-live2d');
    expect(
      ((writes['live2d']!['customLive2d'] as Map<String, dynamic>)['nested']
          as Map<String, dynamic>)['deep'],
      'keep-deep-live2d',
    );
    expect(writes['spine']!['renderScale'], closeTo(1.25, 1e-9));
    expect(writes['spine']!['extra'], 'keep-spine');
    expect(
      ((writes['spine']!['customSpine'] as Map<String, dynamic>)['nested']
          as Map<String, dynamic>)['deep'],
      'keep-deep-spine',
    );
    expect(
      (writes['spine']!['scalePos'] as Map<String, dynamic>)['custom'],
      'keep-scale-custom',
    );
  });

  testWidgets('a present wrong-type value fails closed before settings.set', (
    tester,
  ) async {
    final sections = initialSections();
    (sections['live2d'] as Map<String, dynamic>)['live2dShadowEnabled'] =
        'oops';
    final writes = <String, Map<String, dynamic>>{};
    await pumpEditor(tester, sections: sections, writes: writes);

    await tapSave(tester, 'Save Live2D');

    expect(
      writes.containsKey('live2d'),
      isFalse,
      reason: 'no invalid draft is written',
    );
    expect(
      find.text('Some values are invalid. Check each field and try again.'),
      findsOneWidget,
    );
  });

  testWidgets('stage-window width below the daemon minimum is clamped', (
    tester,
  ) async {
    final writes = <String, Map<String, dynamic>>{};
    await pumpEditor(tester, sections: initialSections(), writes: writes);

    await editField(tester, 'Window width (px)', '50');
    await tapSave(tester, 'Save stage window');

    expect(writes['stage-window']!['width'], 200.0);
  });

  testWidgets('a non-bool stage-window visible fails closed', (tester) async {
    final sections = initialSections();
    (sections['stage-window'] as Map<String, dynamic>)['visible'] = 'oops';
    final writes = <String, Map<String, dynamic>>{};
    await pumpEditor(tester, sections: sections, writes: writes);

    await tapSave(tester, 'Save stage window');

    expect(
      writes.containsKey('stage-window'),
      isFalse,
      reason: 'no invalid draft is written',
    );
    expect(
      find.text('Some values are invalid. Check each field and try again.'),
      findsOneWidget,
    );
  });

  testWidgets(
    'a failed second save keeps the first write and blocks the second',
    (tester) async {
      final sections = initialSections();
      (sections['live2d'] as Map<String, dynamic>)['live2dShadowEnabled'] =
          'oops';
      final writes = <String, Map<String, dynamic>>{};
      await pumpEditor(tester, sections: sections, writes: writes);

      await editField(tester, 'Render scale', '1.25');
      await tapSave(tester, 'Save Spine');

      await editField(tester, 'Follow speed', '0.75');
      await tapSave(tester, 'Save Live2D');

      expect(
        writes.map(
          (key, value) => MapEntry(key, value['renderScale']),
        ),
        <String, dynamic>{'spine': 1.25},
      );
    },
  );
}
