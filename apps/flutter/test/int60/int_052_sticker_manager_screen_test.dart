// SPDX-License-Identifier: MIT

// Deterministic widget integration tests for StickerManagerScreen
// (sticker_manager_screen.dart). Covers listing sticker packs/items, adding
// and deleting stickers, the empty state, and error handling — all against
// the real widget with a deterministic fake DaemonClient (no live daemon, no
// platform file dialog).

import 'dart:convert';

import 'package:flutter_test/flutter_test.dart';
// ignore: deprecated_member_use — material_ui replacement is not a project dependency.
import 'package:material_ui/material_ui.dart';

import 'package:anima_control/daemon_client/daemon_client.dart';
import 'package:anima_control/features/stickers/sticker_manager_screen.dart';

import '../support/fakes.dart';

Map<String, dynamic> _row({
  required String id,
  required String name,
  required int size,
}) =>
    <String, dynamic>{
      'id': id,
      'name': name,
      'size': size,
      'createdAt': 1700000000,
      'updatedAt': 1700000001,
    };

RpcReply _ok(String action, Object? data) =>
    RpcReply(action: action, ok: true, data: data);

RpcReply _err(String action, String code, String message) => RpcReply(
  action: action,
  ok: false,
  error: RpcError(code: code, message: message),
);

/// Records every (action, payload) and delegates to [handler].
class _Harness {
  _Harness({
    this.initial = const <Map<String, dynamic>>[],
    this.handler,
  });

  final RpcReply? Function(String action, Map<String, dynamic>? payload)?
      handler;
  final List<Map<String, dynamic>> initial;
  final List<(String, Map<String, dynamic>?)> calls =
      <(String, Map<String, dynamic>?)>[];

  final FakeChatClient client = FakeChatClient();

  void attach() {
    client.onCall = (action, payload) {
      calls.add((action, payload));
      final custom = handler?.call(action, payload);
      if (custom != null) return custom;
      return switch (action) {
        'stickers.list' => _ok(action, <String, dynamic>{
          'stickers': initial,
        }),
        'stickers.put' => _ok(action, <String, dynamic>{
          'sticker': _row(
            id: payload?['id'] as String,
            name: payload?['name'] as String,
            size: (payload?['dataB64'] as String).isEmpty
                ? 0
                : base64Decode(payload!['dataB64'] as String).length,
          ),
        }),
        'stickers.get' => _ok(action, <String, dynamic>{
          'id': payload?['id'],
          'name': 'Wave',
          'dataB64': base64Encode(<int>[1, 2, 3]),
        }),
        'stickers.delete' => _ok(action, <String, dynamic>{
          'deleted': true,
        }),
        _ => _ok(action, null),
      };
    };
  }

  List<(String, Map<String, dynamic>?)> callsFor(String action) =>
      calls.where((c) => c.$1 == action).toList();

  void dispose() => client.dispose();
}

Future<void> _pump(
  WidgetTester tester,
  _Harness h, {
  StickerFilePicker? picker,
}) async {
  tester.view.physicalSize = const Size(800, 2400);
  tester.view.devicePixelRatio = 1;
  addTearDown(tester.view.resetPhysicalSize);
  addTearDown(tester.view.resetDevicePixelRatio);
  await tester.pumpWidget(
    MaterialApp(
      home: StickerManagerScreen(client: h.client, pickStickerFile: picker),
    ),
  );
  await tester.pump();
  await tester.pump(const Duration(milliseconds: 1));
}

void main() {
  group('listing sticker packs/items', () {
    testWidgets('empty list shows the placeholder tile', (tester) async {
      final h = _Harness()..attach();
      addTearDown(h.dispose);
      await _pump(tester, h);
      expect(find.text('No stickers yet.'), findsOneWidget);
      expect(find.byType(ListTile), findsOneWidget);
      expect(h.callsFor('stickers.list').length, 1);
      expect(h.callsFor('stickers.list').single.$2, isNull);
    });

    testWidgets('lists every sticker with id and byte size', (tester) async {
      final h = _Harness(
        initial: <Map<String, dynamic>>[
          _row(id: 'wave', name: 'Wave', size: 42),
          _row(id: 'nod', name: 'Nod', size: 7),
        ],
      )..attach();
      addTearDown(h.dispose);
      await _pump(tester, h);
      expect(find.text('Wave'), findsOneWidget);
      expect(find.text('wave · 42 bytes'), findsOneWidget);
      expect(find.text('Nod'), findsOneWidget);
      expect(find.text('nod · 7 bytes'), findsOneWidget);
      expect(find.byKey(const ValueKey<String>('sticker-wave')), findsOneWidget);
      expect(find.byKey(const ValueKey<String>('sticker-nod')), findsOneWidget);
      expect(find.text('No stickers yet.'), findsNothing);
    });

    testWidgets('malformed list rows are skipped, valid rows render', (
      tester,
    ) async {
      final h = _Harness(
        initial: <Map<String, dynamic>>[
          <String, dynamic>{
            'id': '',
            'name': 'Bad',
            'size': 1,
            'createdAt': 1,
            'updatedAt': 1,
          },
          _row(id: 'ok', name: 'Okay', size: 3),
          <String, dynamic>{'id': 'x', 'name': 'Bad2'},
        ],
      )..attach();
      addTearDown(h.dispose);
      await _pump(tester, h);
      expect(find.text('Okay'), findsOneWidget);
      expect(find.text('Bad'), findsNothing);
      expect(find.text('Bad2'), findsNothing);
    });
  });

  group('adding stickers', () {
    testWidgets('cancelled picker shows the cancelled status, no RPC', (
      tester,
    ) async {
      final h = _Harness()..attach();
      addTearDown(h.dispose);
      await _pump(tester, h, picker: () async => null);
      await tester.tap(find.byKey(const Key('stickers-add')));
      await tester.pump();
      await tester.pump(const Duration(milliseconds: 1));
      expect(
        find.text('Add cancelled; no file was selected.'),
        findsOneWidget,
      );
      expect(h.callsFor('stickers.put'), isEmpty);
    });

    testWidgets('typed id and name override the derived values (trimmed)', (
      tester,
    ) async {
      final h = _Harness()..attach();
      addTearDown(h.dispose);
      await _pump(
        tester,
        h,
        picker: () async => (name: 'file.webp', bytes: <int>[1]),
      );
      await tester.enterText(
        find.byKey(const Key('sticker-id-field')),
        '  custom-id ',
      );
      await tester.enterText(
        find.byKey(const Key('sticker-name-field')),
        '  Custom Name  ',
      );
      await tester.tap(find.byKey(const Key('stickers-add')));
      await tester.pump();
      await tester.pump(const Duration(milliseconds: 1));
      final puts = h.callsFor('stickers.put');
      expect(puts.length, 1);
      expect(puts.single.$2?['id'], 'custom-id');
      expect(puts.single.$2?['name'], 'Custom Name');
      expect(find.text('Custom Name'), findsOneWidget);
      expect(find.text('Sticker saved.'), findsOneWidget);
    });
  });

  group('deleting stickers', () {
    testWidgets('confirm deletes the tile and shows the status', (
      tester,
    ) async {
      final h = _Harness(
        initial: <Map<String, dynamic>>[
          _row(id: 'wave', name: 'Wave', size: 3),
          _row(id: 'nod', name: 'Nod', size: 1),
        ],
      )..attach();
      addTearDown(h.dispose);
      await _pump(tester, h);
      await tester.tap(
        find.byKey(const ValueKey<String>('sticker-delete-wave')),
      );
      await tester.pumpAndSettle();
      await tester.tap(find.byKey(const Key('sticker-delete-confirm')));
      await tester.pump();
      await tester.pump(const Duration(milliseconds: 1));
      final deletes = h.callsFor('stickers.delete');
      expect(deletes.length, 1);
      expect(deletes.single.$2, <String, dynamic>{'id': 'wave'});
      expect(find.text('Sticker deleted.'), findsOneWidget);
      expect(find.text('Wave'), findsNothing);
      expect(find.text('Nod'), findsOneWidget);
    });

    testWidgets('delete RPC failure shows the safe error, tile stays', (
      tester,
    ) async {
      final h = _Harness(
        initial: <Map<String, dynamic>>[_row(id: 'wave', name: 'Wave', size: 3)],
        handler: (a, p) =>
            a == 'stickers.delete'
                ? const RpcReply(
                    action: 'stickers.delete',
                    ok: false,
                    error: RpcError(
                      code: 'rpc_actions_disabled',
                      message: 'disabled secret',
                    ),
                  )
                : null,
      )..attach();
      addTearDown(h.dispose);
      await _pump(tester, h);
      await tester.tap(
        find.byKey(const ValueKey<String>('sticker-delete-wave')),
      );
      await tester.pumpAndSettle();
      await tester.tap(find.byKey(const Key('sticker-delete-confirm')));
      await tester.pump();
      await tester.pump(const Duration(milliseconds: 1));
      expect(
        find.text(
          'The daemon refused this action. Ask the operator to enable it.',
        ),
        findsOneWidget,
      );
      expect(find.textContaining('secret'), findsNothing);
      expect(find.text('Wave'), findsOneWidget);
    });
  });

  group('error handling', () {
    testWidgets('list RPC failure shows the safe error text', (tester) async {
      final h = _Harness(
        handler: (a, p) =>
            a == 'stickers.list'
                ? _err(a, 'rpc_unknown_method', 'nope /home/secret')
                : null,
      )..attach();
      addTearDown(h.dispose);
      await _pump(tester, h);
      expect(find.byKey(const Key('stickers-error')), findsOneWidget);
      expect(
        find.text('The daemon could not complete the request.'),
        findsOneWidget,
      );
      expect(find.textContaining('/home/secret'), findsNothing);
      // A failed load still leaves the (empty) library visible.
      expect(find.text('No stickers yet.'), findsOneWidget);
    });
  });
}
