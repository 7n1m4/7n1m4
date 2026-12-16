// SPDX-License-Identifier: MIT

// Coverage for StickerManagerScreen (W182).
//
// The screen loads `stickers.list` in initState, renders each sticker as a
// tile, adds via an injected file picker (`pickStickerFile` seam) +
// `stickers.put`, previews via `stickers.get`, and deletes via
// `stickers.delete` behind a confirmation dialog. Tests drive a
// FakeChatClient (`onCall`) so every RPC payload/reply is explicit, and
// inject the picker so no platform file dialog is ever opened. Loading,
// success, error, empty, cancel and unmount branches are covered;
// there is no enabled-toggle or search field in this screen.

import 'dart:async';
import 'dart:convert';
import 'dart:typed_data';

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

  final RpcReply? Function(String action, Map<String, dynamic>? payload)? handler;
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

/// Client whose `call` can be gated per action behind a [Completer], so the
/// screen's async busy/loading states are observable mid-flight.
class _GatedClient extends FakeChatClient {
  final Map<String, Completer<RpcReply>> gates = <String, Completer<RpcReply>>{};
  final List<(String, Map<String, dynamic>?)> calls =
      <(String, Map<String, dynamic>?)>[];

  @override
  Future<RpcReply> call(String action, {Map<String, dynamic>? payload}) {
    calls.add((action, payload));
    final gate = gates[action];
    if (gate != null) return gate.future;
    return Future<RpcReply>.value(_ok(action, null));
  }
}

Future<void> _pumpGated(WidgetTester tester, _GatedClient client) async {
  tester.view.physicalSize = const Size(800, 2400);
  tester.view.devicePixelRatio = 1;
  addTearDown(tester.view.resetPhysicalSize);
  addTearDown(tester.view.resetDevicePixelRatio);
  await tester.pumpWidget(
    MaterialApp(home: StickerManagerScreen(client: client)),
  );
  await tester.pump();
}

void main() {
  group('loading and list', () {
    testWidgets('shows a spinner while the initial list is in flight', (
      tester,
    ) async {
      final client = _GatedClient();
      addTearDown(client.dispose);
      final gate = Completer<RpcReply>();
      client.gates['stickers.list'] = gate;
      await _pumpGated(tester, client);
      expect(find.byType(CircularProgressIndicator), findsOneWidget);
      expect(find.text('Stickers'), findsOneWidget);
      gate.complete(_ok('stickers.list', <String, dynamic>{
        'stickers': <dynamic>[],
      }));
      await tester.pump();
      await tester.pump(const Duration(milliseconds: 1));
      expect(find.byType(CircularProgressIndicator), findsNothing);
      expect(find.text('No stickers yet.'), findsOneWidget);
    });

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
          <String, dynamic>{'id': '', 'name': 'Bad', 'size': 1, 'createdAt': 1, 'updatedAt': 1},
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

    testWidgets('refresh button reloads the list', (tester) async {
      final h = _Harness(
        initial: <Map<String, dynamic>>[_row(id: 'a', name: 'A', size: 1)],
      )..attach();
      addTearDown(h.dispose);
      await _pump(tester, h);
      await tester.tap(find.byKey(const Key('stickers-refresh')));
      await tester.pump();
      await tester.pump(const Duration(milliseconds: 1));
      expect(h.callsFor('stickers.list').length, 2);
      expect(find.text('A'), findsOneWidget);
    });

    testWidgets('unmount during load does not throw or set state', (
      tester,
    ) async {
      final client = _GatedClient();
      addTearDown(client.dispose);
      final gate = Completer<RpcReply>();
      client.gates['stickers.list'] = gate;
      await _pumpGated(tester, client);
      expect(find.byType(CircularProgressIndicator), findsOneWidget);
      await tester.pumpWidget(const MaterialApp(home: SizedBox()));
      await tester.pump();
      expect(find.text('Stickers'), findsNothing);
      // Completing after unmount must not setState on a disposed widget.
      gate.complete(_ok('stickers.list', <String, dynamic>{
        'stickers': <dynamic>[_row(id: 'x', name: 'X', size: 1)],
      }));
      await tester.pump();
      expect(find.text('X'), findsNothing);
    });
  });

  group('add flow', () {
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

    testWidgets('picker throwing shows the read-error text, no RPC', (
      tester,
    ) async {
      final h = _Harness()..attach();
      addTearDown(h.dispose);
      await _pump(
        tester,
        h,
        picker: () async => throw StateError('dialog gone'),
      );
      await tester.tap(find.byKey(const Key('stickers-add')));
      await tester.pump();
      await tester.pump(const Duration(milliseconds: 1));
      expect(
        find.text('Could not read the sticker file.'),
        findsOneWidget,
      );
      expect(h.callsFor('stickers.put'), isEmpty);
    });

    testWidgets('empty picked file is rejected before any RPC', (
      tester,
    ) async {
      final h = _Harness()..attach();
      addTearDown(h.dispose);
      await _pump(
        tester,
        h,
        picker: () async => (name: 'blank.png', bytes: <int>[]),
      );
      await tester.tap(find.byKey(const Key('stickers-add')));
      await tester.pump();
      await tester.pump(const Duration(milliseconds: 1));
      expect(
        find.text('blank.png is empty; nothing was saved.'),
        findsOneWidget,
      );
      expect(h.callsFor('stickers.put'), isEmpty);
    });

    testWidgets('blank id/name derive slug and file name; put saves', (
      tester,
    ) async {
      final h = _Harness()..attach();
      addTearDown(h.dispose);
      final bytes = Uint8List.fromList(<int>[9, 8, 7]);
      await _pump(
        tester,
        h,
        picker: () async => (name: 'My Wave!.PNG', bytes: bytes),
      );
      await tester.tap(find.byKey(const Key('stickers-add')));
      await tester.pump();
      await tester.pump(const Duration(milliseconds: 1));
      final puts = h.callsFor('stickers.put');
      expect(puts.length, 1);
      expect(puts.single.$2, <String, dynamic>{
        'id': 'my-wave',
        'name': 'My Wave!.PNG',
        'dataB64': base64Encode(bytes),
      });
      expect(find.text('Sticker saved.'), findsOneWidget);
      expect(find.text('My Wave!.PNG'), findsOneWidget);
      expect(find.byKey(const ValueKey<String>('sticker-my-wave')), findsOneWidget);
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

    testWidgets('re-adding an existing id replaces its tile', (tester) async {
      final h = _Harness(
        initial: <Map<String, dynamic>>[_row(id: 'wave', name: 'Old', size: 1)],
      )..attach();
      addTearDown(h.dispose);
      await _pump(
        tester,
        h,
        picker: () async => (name: 'wave.png', bytes: <int>[5, 5]),
      );
      await tester.tap(find.byKey(const Key('stickers-add')));
      await tester.pump();
      await tester.pump(const Duration(milliseconds: 1));
      expect(find.text('Old'), findsNothing);
      expect(find.text('wave.png'), findsOneWidget);
      expect(
        find.byKey(const ValueKey<String>('sticker-wave')),
        findsOneWidget,
      );
    });

    testWidgets('put RPC failure shows the safe error, list unchanged', (
      tester,
    ) async {
      final h = _Harness(
        initial: <Map<String, dynamic>>[_row(id: 'keep', name: 'Keep', size: 2)],
        handler: (a, p) =>
            a == 'stickers.put'
                ? _err(a, 'auth_rejected', 'token=abc123')
                : null,
      )..attach();
      addTearDown(h.dispose);
      await _pump(
        tester,
        h,
        picker: () async => (name: 'new.png', bytes: <int>[1]),
      );
      await tester.tap(find.byKey(const Key('stickers-add')));
      await tester.pump();
      await tester.pump(const Duration(milliseconds: 1));
      expect(
        find.text(
          'The daemon rejected the connection. Check the auth token.',
        ),
        findsOneWidget,
      );
      expect(find.textContaining('abc123'), findsNothing);
      expect(find.text('Keep'), findsOneWidget);
      expect(find.text('new.png'), findsNothing);
    });

    testWidgets('a name that slugifies to empty falls back to "sticker"', (
      tester,
    ) async {
      final h = _Harness()..attach();
      addTearDown(h.dispose);
      await _pump(
        tester,
        h,
        picker: () async => (name: '!!!.png', bytes: <int>[3]),
      );
      await tester.tap(find.byKey(const Key('stickers-add')));
      await tester.pump();
      await tester.pump(const Duration(milliseconds: 1));
      expect(h.callsFor('stickers.put').single.$2?['id'], 'sticker');
      expect(find.text('Sticker saved.'), findsOneWidget);
    });
  });

  group('preview', () {
    testWidgets('tapping a tile fetches and shows the preview dialog', (
      tester,
    ) async {
      final h = _Harness(
        initial: <Map<String, dynamic>>[_row(id: 'wave', name: 'Wave', size: 3)],
      )..attach();
      addTearDown(h.dispose);
      await _pump(tester, h);
      await tester.tap(find.text('Wave'));
      await tester.pump();
      await tester.pump(const Duration(milliseconds: 1));
      final gets = h.callsFor('stickers.get');
      expect(gets.length, 1);
      expect(gets.single.$2, <String, dynamic>{'id': 'wave'});
      expect(find.text('Close'), findsOneWidget);
      // Bytes [1,2,3] are not a decodable image; allow the decode error to
      // settle, then the Image errorBuilder substitutes the unavailable text.
      await tester.runAsync(() async {
        await Future<void>.delayed(const Duration(milliseconds: 50));
      });
      await tester.pump();
      expect(
        find.text('Preview unavailable for this sticker.'),
        findsOneWidget,
      );
      await tester.tap(find.text('Close'));
      await tester.pumpAndSettle();
      expect(find.text('Close'), findsNothing);
    });

    testWidgets('invalid base64 from get shows the guard error', (
      tester,
    ) async {
      final h = _Harness(
        initial: <Map<String, dynamic>>[_row(id: 'wave', name: 'Wave', size: 3)],
        handler: (a, p) =>
            a == 'stickers.get'
                ? _ok(a, <String, dynamic>{
                    'id': 'wave',
                    'name': 'Wave',
                    'dataB64': '!!!not-base64!!!',
                  })
                : null,
      )..attach();
      addTearDown(h.dispose);
      await _pump(tester, h);
      await tester.tap(find.text('Wave'));
      await tester.pump();
      await tester.pump(const Duration(milliseconds: 1));
      expect(
        find.text(
          'Sticker data is not valid base64; nothing was shown.',
        ),
        findsOneWidget,
      );
      expect(find.text('Close'), findsNothing);
      expect(find.text('Wave'), findsOneWidget);
    });

    testWidgets('get RPC failure shows the safe error, no dialog', (
      tester,
    ) async {
      final h = _Harness(
        initial: <Map<String, dynamic>>[_row(id: 'wave', name: 'Wave', size: 3)],
        handler: (a, p) => a == 'stickers.get' ? _err(a, 'rpc_bad_payload', 'x') : null,
      )..attach();
      addTearDown(h.dispose);
      await _pump(tester, h);
      await tester.tap(find.text('Wave'));
      await tester.pump();
      await tester.pump(const Duration(milliseconds: 1));
      expect(
        find.text('The daemon could not complete the request.'),
        findsOneWidget,
      );
      expect(find.text('Close'), findsNothing);
    });
  });

  group('delete', () {
    testWidgets('cancel in the confirm dialog sends no delete RPC', (
      tester,
    ) async {
      final h = _Harness(
        initial: <Map<String, dynamic>>[_row(id: 'wave', name: 'Wave', size: 3)],
      )..attach();
      addTearDown(h.dispose);
      await _pump(tester, h);
      await tester.tap(
        find.byKey(const ValueKey<String>('sticker-delete-wave')),
      );
      await tester.pumpAndSettle();
      expect(find.text('Delete sticker?'), findsOneWidget);
      expect(
        find.text('Delete "Wave"? This cannot be undone.'),
        findsOneWidget,
      );
      await tester.tap(find.text('Cancel'));
      await tester.pumpAndSettle();
      expect(h.callsFor('stickers.delete'), isEmpty);
      expect(find.text('Wave'), findsOneWidget);
    });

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

    testWidgets('delete reporting already-gone keeps tile, shows status', (
      tester,
    ) async {
      final h = _Harness(
        initial: <Map<String, dynamic>>[_row(id: 'wave', name: 'Wave', size: 3)],
        handler: (a, p) =>
            a == 'stickers.delete'
                ? _ok(a, <String, dynamic>{'deleted': false})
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
      expect(find.text('Sticker Wave was already gone.'), findsOneWidget);
      expect(find.text('Wave'), findsOneWidget);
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

  group('busy state', () {
    testWidgets('fields and buttons disable while an add is in flight', (
      tester,
    ) async {
      final client = _GatedClient();
      addTearDown(client.dispose);
      final listGate = Completer<RpcReply>();
      client.gates['stickers.list'] = listGate;
      final putGate = Completer<RpcReply>();
      client.gates['stickers.put'] = putGate;
      tester.view.physicalSize = const Size(800, 2400);
      tester.view.devicePixelRatio = 1;
      addTearDown(tester.view.resetPhysicalSize);
      addTearDown(tester.view.resetDevicePixelRatio);
      await tester.pumpWidget(
        MaterialApp(
          home: StickerManagerScreen(
            client: client,
            pickStickerFile: () async => (name: 'x.png', bytes: <int>[1]),
          ),
        ),
      );
      await tester.pump();
      listGate.complete(_ok('stickers.list', <String, dynamic>{
        'stickers': <dynamic>[],
      }));
      await tester.pump();
      await tester.pump(const Duration(milliseconds: 1));
      await tester.tap(find.byKey(const Key('stickers-add')));
      await tester.pump();
      // Put is gated: busy=true, fields and buttons disabled.
      final idField = tester.widget<TextField>(
        find.byKey(const Key('sticker-id-field')),
      );
      final nameField = tester.widget<TextField>(
        find.byKey(const Key('sticker-name-field')),
      );
      final addButton = tester.widget<FilledButton>(
        find.byKey(const Key('stickers-add')),
      );
      final refresh = tester.widget<IconButton>(
        find.byKey(const Key('stickers-refresh')),
      );
      expect(idField.enabled, isFalse);
      expect(nameField.enabled, isFalse);
      expect(addButton.onPressed, isNull);
      expect(refresh.onPressed, isNull);
      putGate.complete(_ok('stickers.put', <String, dynamic>{
        'sticker': _row(id: 'x', name: 'x.png', size: 1),
      }));
      await tester.pump();
      await tester.pump(const Duration(milliseconds: 1));
      expect(find.text('Sticker saved.'), findsOneWidget);
      expect(
        tester
            .widget<TextField>(find.byKey(const Key('sticker-id-field')))
            .enabled,
        isTrue,
      );
    });

    testWidgets('refresh reloads after a completed add', (tester) async {
      final h = _Harness()..attach();
      addTearDown(h.dispose);
      await _pump(
        tester,
        h,
        picker: () async => (name: 'x.png', bytes: <int>[1]),
      );
      await tester.tap(find.byKey(const Key('stickers-add')));
      await tester.pump();
      await tester.pump(const Duration(milliseconds: 1));
      await tester.tap(find.byKey(const Key('stickers-refresh')));
      await tester.pump();
      await tester.pump(const Duration(milliseconds: 1));
      expect(h.callsFor('stickers.list').length, 2);
      expect(find.text('Sticker saved.'), findsOneWidget);
    });
  });
}
