// SPDX-License-Identifier: MIT

// TDD sweep for ProvidersScreen error/edge paths not covered by the happy
// paths in providers_screen_test.dart / provider_selection_test.dart:
// add-instance and delete-instance dialog cancel/confirm/empty guards,
// settings.set failures (DaemonClientException, generic throw, false),
// favorite guards for empty provider/model and the '*' model, duplicate
// favorite upsert, and the busy debounce on Save.

import 'dart:async';

import 'package:material_ui/material_ui.dart';
import 'package:flutter_test/flutter_test.dart';

import 'package:anima_control/daemon_client/daemon_client.dart';
import 'package:anima_control/features/providers/providers_screen.dart';

import '../support/fakes.dart';

class _Client extends FakeChatClient {
  final List<({String action, Map<String, dynamic>? payload})> calls =
      <({String action, Map<String, dynamic>? payload})>[];
  RpcReply Function(String action, Map<String, dynamic>? payload) handler =
      (action, payload) => _ok(action, <String, dynamic>{'ok': true, 'id': 'p-saved'});
  Future<RpcReply> Function(String action, Map<String, dynamic>? payload)?
      asyncHandler;
  Completer<RpcReply>? heldSave;

  List<Map<String, dynamic>> providersReply = <Map<String, dynamic>>[];
  Map<String, Map<String, dynamic>> settingsBySection =
      <String, Map<String, dynamic>>{};

  Object? settingsSetError;
  bool settingsSetResult = true;

  @override
  Future<RpcReply> call(String action, {Map<String, dynamic>? payload}) async {
    calls.add((action: action, payload: payload));
    if (action == 'providers.save' && heldSave != null) {
      return heldSave!.future;
    }
    final pending = asyncHandler;
    if (pending != null) return pending(action, payload);
    return handler(action, payload);
  }

  @override
  Future<Map<String, dynamic>> settingsGet(String section) async {
    calls.add((
      action: 'settings.get',
      payload: <String, dynamic>{'section': section},
    ));
    return settingsBySection[section] ?? const <String, dynamic>{};
  }

  @override
  Future<bool> settingsSet(String section, Map<String, dynamic> settings) async {
    calls.add((
      action: 'settings.set',
      payload: <String, dynamic>{'section': section, 'settings': settings},
    ));
    final error = settingsSetError;
    if (error != null) throw error;
    return settingsSetResult;
  }

  List<({String action, Map<String, dynamic>? payload})> of(String action) =>
      calls.where((c) => c.action == action).toList();
}

RpcReply _ok(String action, Object? data) =>
    RpcReply(action: action, ok: true, data: data);
RpcReply _err(String action, String message) => RpcReply(
  action: action,
  ok: false,
  error: RpcError(code: 'rpc_bad_payload', message: message),
);

Map<String, dynamic> _row({String? instanceId, String? label}) =>
    <String, dynamic>{
      'id': 'p-openai',
      'kind': 'open-ai-compatible',
      'model': 'gpt',
      'baseUrl': 'https://api.openai.com/v1',
      'enabled': true,
      if (instanceId != null) 'instanceId': instanceId,
      if (label != null) 'label': label,
    };

Map<String, dynamic> _favorite(String provider, String model) =>
    <String, dynamic>{
      'id': 'fav-1',
      'name': 'Old name',
      'provider': provider,
      'model': model,
      'serverWebSearch': true,
    };

Future<_Client> _pump(
  WidgetTester tester, {
  List<Map<String, dynamic>> providers = const <Map<String, dynamic>>[],
  Map<String, Map<String, dynamic>> settings =
      const <String, Map<String, dynamic>>{},
}) async {
  final client = _Client();
  addTearDown(client.dispose);
  client.providersReply = providers;
  client.settingsBySection = Map<String, Map<String, dynamic>>.from(settings);
  client.handler = (action, payload) {
    if (action == 'providers.list') {
      return _ok(action, <String, dynamic>{'providers': client.providersReply});
    }
    if (action == 'providers.delete') {
      return _ok(action, <String, dynamic>{'ok': true, 'deleted': true});
    }
    if (action == 'providers.models') {
      return _ok(action, <String, dynamic>{
        'providerId': payload?['providerId'] ?? 'p-openai',
        'models': <Map<String, dynamic>>[],
      });
    }
    return _ok(action, <String, dynamic>{'ok': true, 'id': 'p-saved'});
  };
  await tester.pumpWidget(
    MaterialApp(home: Scaffold(body: ProvidersScreen(client: client))),
  );
  await tester.pumpAndSettle();
  return client;
}

Future<void> _reveal(
  WidgetTester tester,
  Finder finder, {
  Offset dragOffset = const Offset(0, -400),
}) async {
  final scroll = find.byType(Scrollable).first;
  for (var i = 0; i < 40 && finder.evaluate().isEmpty; i++) {
    await tester.drag(scroll, dragOffset);
    await tester.pumpAndSettle();
  }
  if (finder.evaluate().isNotEmpty) {
    await tester.ensureVisible(finder.first);
    await tester.pumpAndSettle();
  }
}

Future<void> _revealTop(WidgetTester tester, Finder finder) =>
    _reveal(tester, finder, dragOffset: const Offset(0, 400));

DropdownButtonFormField<String> _activeField(WidgetTester tester, String label) =>
    tester
        .widgetList<DropdownButtonFormField<String>>(
          find.byType(DropdownButtonFormField<String>),
        )
        .firstWhere((d) => d.decoration.labelText == label);

Future<void> _pickActive(WidgetTester tester, String providerId) async {
  _activeField(tester, 'Provider for chat').onChanged!(providerId);
  await tester.pumpAndSettle();
}

Future<void> _tapUseForChat(WidgetTester tester) async {
  final button = find.widgetWithText(FilledButton, 'Use for chat');
  await _reveal(tester, button);
  tester.widget<FilledButton>(button).onPressed!();
  await tester.pumpAndSettle();
}

Future<void> _tapSaveCurrentFavorite(WidgetTester tester) async {
  final button = find.byKey(const Key('save-current-favorite'));
  await _reveal(tester, button);
  tester.widget<OutlinedButton>(button).onPressed!();
  await tester.pumpAndSettle();
}

Future<void> _editFirstRow(WidgetTester tester) async {
  final edit = find.widgetWithText(TextButton, 'Edit');
  await _reveal(tester, edit);
  tester.widget<TextButton>(edit).onPressed!();
  await tester.pumpAndSettle();
}

Future<void> _openAddInstance(WidgetTester tester, String keyId) async {
  final button = find.byKey(Key('add-instance-$keyId'));
  await _reveal(tester, button);
  tester.widget<TextButton>(button).onPressed!();
  await tester.pumpAndSettle();
  expect(find.byType(AlertDialog), findsOneWidget);
}

Future<void> _openDeleteInstance(WidgetTester tester, String keyId) async {
  final button = find.byKey(Key('delete-instance-$keyId'));
  await _reveal(tester, button);
  tester.widget<TextButton>(button).onPressed!();
  await tester.pumpAndSettle();
  expect(find.byType(AlertDialog), findsOneWidget);
  expect(find.text('Delete instance?'), findsOneWidget);
}

void main() {
  // ---- Add-instance dialog -------------------------------------------------

  testWidgets('add instance Cancel dismisses dialog and never saves', (
    tester,
  ) async {
    final client = await _pump(tester, providers: <Map<String, dynamic>>[_row()]);
    await _openAddInstance(tester, 'p-openai');
    await tester.enterText(find.widgetWithText(TextField, 'Label'), 'Work');

    tester
        .widget<TextButton>(find.widgetWithText(TextButton, 'Cancel'))
        .onPressed!();
    await tester.pumpAndSettle();

    expect(find.byType(AlertDialog), findsNothing);
    expect(client.of('providers.save'), isEmpty);
    expect(find.textContaining('Added instance'), findsNothing);
  });

  testWidgets('add instance with whitespace-only label never saves', (
    tester,
  ) async {
    final client = await _pump(tester, providers: <Map<String, dynamic>>[_row()]);
    await _openAddInstance(tester, 'p-openai');
    await tester.enterText(find.widgetWithText(TextField, 'Label'), '   ');

    tester
        .widget<FilledButton>(find.widgetWithText(FilledButton, 'Add'))
        .onPressed!();
    await tester.pumpAndSettle();

    expect(find.byType(AlertDialog), findsNothing);
    expect(client.of('providers.save'), isEmpty);
    expect(find.textContaining('Added instance'), findsNothing);
  });

  testWidgets('add instance trims the label before saving', (tester) async {
    final client = await _pump(tester, providers: <Map<String, dynamic>>[_row()]);
    await _openAddInstance(tester, 'p-openai');
    await tester.enterText(
      find.widgetWithText(TextField, 'Label'),
      '  Work  ',
    );

    tester
        .widget<FilledButton>(find.widgetWithText(FilledButton, 'Add'))
        .onPressed!();
    await tester.pumpAndSettle();

    final saves = client.of('providers.save');
    expect(saves, hasLength(1));
    expect(saves.single.payload?['id'], 'p-openai');
    expect(saves.single.payload?['kind'], 'open-ai-compatible');
    expect(saves.single.payload?['label'], 'Work');
    expect(saves.single.payload?['enabled'], isTrue);
    expect(
      (saves.single.payload?['instanceId'] as String).startsWith('p-openai:'),
      isTrue,
    );
    final status = find.text('Added instance Work');
    await _revealTop(tester, status);
    expect(status, findsOneWidget);
  });

  testWidgets('add instance RPC failure shows sanitized error, no Added status', (
    tester,
  ) async {
    final client = await _pump(tester, providers: <Map<String, dynamic>>[_row()]);
    final original = client.handler;
    client.handler = (action, payload) {
      if (action == 'providers.save') {
        return _err(action, 'failed https://api.example.com key sk-LEAKED');
      }
      return original(action, payload);
    };
    await _openAddInstance(tester, 'p-openai');
    await tester.enterText(
      find.widgetWithText(TextField, 'Label'),
      '  Work  ',
    );

    tester
        .widget<FilledButton>(find.widgetWithText(FilledButton, 'Add'))
        .onPressed!();
    await tester.pumpAndSettle();

    expect(client.of('providers.save').single.payload?['label'], 'Work');
    final error = find.text('The daemon could not complete the request.');
    await _revealTop(tester, error);
    expect(error, findsOneWidget);
    expect(find.textContaining('sk-LEAKED'), findsNothing);
    expect(find.textContaining('Added instance'), findsNothing);
  });

  // ---- Delete-instance dialog ---------------------------------------------

  testWidgets('delete instance Cancel dismisses dialog and never deletes', (
    tester,
  ) async {
    final client = await _pump(
      tester,
      providers: <Map<String, dynamic>>[_row(instanceId: 'inst-2', label: 'Second')],
    );
    await _openDeleteInstance(tester, 'inst-2');
    expect(find.textContaining('Delete instance Second'), findsOneWidget);

    tester
        .widget<TextButton>(find.widgetWithText(TextButton, 'Cancel'))
        .onPressed!();
    await tester.pumpAndSettle();

    expect(find.byType(AlertDialog), findsNothing);
    expect(client.of('providers.delete'), isEmpty);
    expect(find.textContaining('Deleted instance'), findsNothing);
  });

  testWidgets('delete instance confirm RPC failure is sanitized', (tester) async {
    final client = await _pump(
      tester,
      providers: <Map<String, dynamic>>[_row(instanceId: 'inst-2', label: 'Second')],
    );
    final original = client.handler;
    client.handler = (action, payload) {
      if (action == 'providers.delete') {
        return _err(action, 'failed https://api.example.com key sk-LEAKED');
      }
      return original(action, payload);
    };
    await _openDeleteInstance(tester, 'inst-2');

    tester
        .widget<FilledButton>(find.widgetWithText(FilledButton, 'Delete'))
        .onPressed!();
    await tester.pumpAndSettle();

    final deletes = client.of('providers.delete');
    expect(deletes, hasLength(1));
    expect(deletes.single.payload, <String, dynamic>{
      'id': 'p-openai',
      'instanceId': 'inst-2',
    });
    final error = find.text('The daemon could not complete the request.');
    await _revealTop(tester, error);
    expect(error, findsOneWidget);
    expect(find.textContaining('sk-LEAKED'), findsNothing);
    expect(find.textContaining('Deleted instance'), findsNothing);
  });

  testWidgets('delete instance generic throw shows connection error', (
    tester,
  ) async {
    final client = await _pump(
      tester,
      providers: <Map<String, dynamic>>[_row(instanceId: 'inst-3')],
    );
    final original = client.handler;
    client.handler = (action, payload) {
      if (action == 'providers.delete') {
        throw StateError('boom token=SECRETLEAK');
      }
      return original(action, payload);
    };
    await _openDeleteInstance(tester, 'inst-3');

    tester
        .widget<FilledButton>(find.widgetWithText(FilledButton, 'Delete'))
        .onPressed!();
    await tester.pumpAndSettle();

    expect(client.of('providers.delete'), hasLength(1));
    final error = find.text('Connection failed. Check the daemon and retry.');
    await _revealTop(tester, error);
    expect(error, findsOneWidget);
    expect(find.textContaining('SECRETLEAK'), findsNothing);
    expect(find.textContaining('Deleted instance'), findsNothing);
  });

  // ---- Form guards ---------------------------------------------------------

  testWidgets('whitespace-only provider id blocks save even with kind set', (
    tester,
  ) async {
    final client = await _pump(tester, providers: <Map<String, dynamic>>[_row()]);
    await _editFirstRow(tester); // fills id + kind from the row
    final idField = find.widgetWithText(TextField, 'Provider ID');
    await _revealTop(tester, idField);
    await tester.enterText(idField, '   ');

    final save = find.widgetWithText(FilledButton, 'Save');
    await _reveal(tester, save);
    tester.widget<FilledButton>(save).onPressed!();
    await tester.pump();

    expect(client.of('providers.save'), isEmpty);
    final error = find.text('Provider id and kind are required.');
    await _revealTop(tester, error);
    expect(error, findsOneWidget);
  });

  testWidgets('whitespace-only provider id blocks form delete', (tester) async {
    final client = await _pump(tester);
    await tester.enterText(find.widgetWithText(TextField, 'Provider ID'), '   ');

    tester
        .widget<OutlinedButton>(find.widgetWithText(OutlinedButton, 'Delete'))
        .onPressed!();
    await tester.pump();

    expect(client.of('providers.delete'), isEmpty);
    expect(find.text('Provider id is required.'), findsOneWidget);
    expect(find.textContaining('Deleted provider'), findsNothing);
  });

  testWidgets('Save is disabled while a save is in flight (busy guard)', (
    tester,
  ) async {
    final client = await _pump(tester, providers: <Map<String, dynamic>>[_row()]);
    await _editFirstRow(tester);
    client.heldSave = Completer<RpcReply>();
    addTearDown(() {
      final held = client.heldSave;
      if (held != null && !held.isCompleted) {
        held.complete(_ok('providers.save', <String, dynamic>{'id': 'p-openai'}));
      }
    });

    final save = find.widgetWithText(FilledButton, 'Save');
    // The edit tap scrolled down to the row; the form Save is back at top.
    await _revealTop(tester, save);
    tester.widget<FilledButton>(save).onPressed!();
    await tester.pump();

    expect(client.of('providers.save'), hasLength(1));
    expect(
      tester.widget<FilledButton>(save).onPressed,
      isNull,
      reason: 'a second tap while busy must be dropped',
    );

    client.heldSave!.complete(
      _ok('providers.save', <String, dynamic>{'id': 'p-openai'}),
    );
    await tester.pumpAndSettle();

    expect(client.of('providers.save'), hasLength(1));
    final status = find.text('Saved provider p-openai');
    await _revealTop(tester, status);
    expect(status, findsOneWidget);
    expect(tester.widget<FilledButton>(save).onPressed, isNotNull);
  });

  // ---- Use for chat: settings.set failures --------------------------------

  testWidgets('Use for chat DaemonClientException is sanitized', (tester) async {
    final client = await _pump(
      tester,
      providers: <Map<String, dynamic>>[_row()],
    );
    await _pickActive(tester, 'p-openai');
    client.settingsSetError = const DaemonClientException(
      kind: DaemonFailureKind.rpc,
      code: 'rpc_bad_payload',
      message: 'settings failed https://api.example.com key sk-LEAKED',
    );

    await _tapUseForChat(tester);

    final writes = client.of('settings.set');
    expect(writes, hasLength(1));
    expect(writes.single.payload?['section'], 'chat-provider');
    final error = find.text('The daemon could not complete the request.');
    await _revealTop(tester, error);
    expect(error, findsOneWidget);
    expect(find.textContaining('sk-LEAKED'), findsNothing);
    expect(find.textContaining('Chat provider:'), findsNothing);
  });

  testWidgets('Use for chat generic settings.set throw is sanitized', (
    tester,
  ) async {
    final client = await _pump(
      tester,
      providers: <Map<String, dynamic>>[_row()],
    );
    await _pickActive(tester, 'p-openai');
    client.settingsSetError = StateError('boom token=SECRETLEAK');

    await _tapUseForChat(tester);

    expect(client.of('settings.set'), hasLength(1));
    final error = find.text('Connection failed. Check the daemon and retry.');
    await _revealTop(tester, error);
    expect(error, findsOneWidget);
    expect(find.textContaining('SECRETLEAK'), findsNothing);
    expect(find.textContaining('Chat provider:'), findsNothing);
  });

  testWidgets('Use for chat settings.set returning false shows save error', (
    tester,
  ) async {
    final client = await _pump(
      tester,
      providers: <Map<String, dynamic>>[_row()],
    );
    await _pickActive(tester, 'p-openai');
    client.settingsSetResult = false;

    await _tapUseForChat(tester);

    final writes = client.of('settings.set');
    expect(writes, hasLength(1));
    expect(
      (writes.single.payload?['settings'] as Map<String, dynamic>)['activeProvider'],
      'p-openai',
    );
    final error = find.text('Could not save the active chat provider.');
    await _revealTop(tester, error);
    expect(error, findsOneWidget);
    expect(find.textContaining('Chat provider:'), findsNothing);
  });

  // ---- Favorite guards -----------------------------------------------------

  testWidgets('save favorite with no selection is guarded, no settings.set', (
    tester,
  ) async {
    final client = await _pump(
      tester,
      providers: <Map<String, dynamic>>[_row()],
    );

    await _tapSaveCurrentFavorite(tester);

    expect(
      client.of('settings.set').where((c) => c.payload?['section'] == 'model-favorites'),
      isEmpty,
    );
    final error = find.text('Pick a provider and model first.');
    await _revealTop(tester, error);
    expect(error, findsOneWidget);
  });

  testWidgets('save favorite with provider but empty model is guarded', (
    tester,
  ) async {
    final client = await _pump(
      tester,
      providers: <Map<String, dynamic>>[_row()],
      settings: <String, Map<String, dynamic>>{
        'chat-provider': <String, dynamic>{'activeProvider': 'p-openai'},
      },
    );

    await _tapSaveCurrentFavorite(tester);

    expect(
      client.of('settings.set').where((c) => c.payload?['section'] == 'model-favorites'),
      isEmpty,
    );
    final error = find.text('Pick a provider and model first.');
    await _revealTop(tester, error);
    expect(error, findsOneWidget);
  });

  testWidgets("save favorite with '*' model is rejected without a write", (
    tester,
  ) async {
    final client = await _pump(
      tester,
      providers: <Map<String, dynamic>>[_row()],
      settings: <String, Map<String, dynamic>>{
        'chat-provider': <String, dynamic>{
          'activeProvider': 'p-openai',
          'activeModel': '*',
        },
      },
    );

    await _tapSaveCurrentFavorite(tester);

    expect(
      client.of('settings.set'),
      isEmpty,
      reason: "the '*' wildcard model must never be written as a favorite",
    );
    final error = find.text('Could not save the favorite.');
    await _revealTop(tester, error);
    expect(error, findsOneWidget);
    expect(find.textContaining('Favorite saved'), findsNothing);
  });

  testWidgets('saving an existing favorite updates it in place, no duplicate', (
    tester,
  ) async {
    final client = await _pump(
      tester,
      providers: <Map<String, dynamic>>[_row()],
      settings: <String, Map<String, dynamic>>{
        'chat-provider': <String, dynamic>{
          'activeProvider': 'p-openai',
          'activeModel': 'gpt',
        },
        'model-favorites': <String, dynamic>{
          'favorites': <Map<String, dynamic>>[_favorite('p-openai', 'gpt')],
        },
      },
    );

    await _tapSaveCurrentFavorite(tester);

    final writes = client
        .of('settings.set')
        .where((c) => c.payload?['section'] == 'model-favorites')
        .toList();
    expect(writes, hasLength(1));
    final saved =
        (writes.single.payload?['settings'] as Map<String, dynamic>)['favorites']
            as List<dynamic>;
    expect(saved, hasLength(1), reason: 'existing pair must not be duplicated');
    final record = saved.single as Map<String, dynamic>;
    expect(record['id'], 'fav-1');
    expect(record['name'], 'p-openai (gpt)');
    expect(record['serverWebSearch'], isTrue);
    final status = find.text('Favorite saved: p-openai (gpt)');
    await _revealTop(tester, status);
    expect(status, findsOneWidget);
  });

  testWidgets('delete favorite settings.set failure keeps the row listed', (
    tester,
  ) async {
    final client = await _pump(
      tester,
      providers: <Map<String, dynamic>>[_row()],
      settings: <String, Map<String, dynamic>>{
        'model-favorites': <String, dynamic>{
          'favorites': <Map<String, dynamic>>[_favorite('p-openai', 'gpt')],
        },
      },
    );
    client.settingsSetError = const DaemonClientException(
      kind: DaemonFailureKind.rpc,
      code: 'rpc_bad_payload',
      message: 'delete failed key sk-LEAKED',
    );

    final delete = find.byKey(const Key('delete-favorite-fav-1'));
    await _reveal(tester, delete);
    tester.widget<TextButton>(delete).onPressed!();
    await tester.pumpAndSettle();

    expect(
      client.of('settings.set').where((c) => c.payload?['section'] == 'model-favorites'),
      hasLength(1),
    );
    final error = find.text('The daemon could not complete the request.');
    await _revealTop(tester, error);
    expect(error, findsOneWidget);
    expect(find.textContaining('sk-LEAKED'), findsNothing);
    expect(find.textContaining('Deleted favorite'), findsNothing);
    // The row must still be listed after the failed delete.
    final subtitle = find.text('p-openai · gpt');
    await _reveal(tester, subtitle);
    expect(subtitle, findsWidgets);
  });
}
